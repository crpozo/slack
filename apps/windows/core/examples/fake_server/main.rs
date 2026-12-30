//! A stand-in for the real server, with invented people, to try the app by hand:
//!
//!   cargo run -p slack-core --example fake_server -- [port, 4310 by default]
//!
//! and the app with MINDFULTECH_SLACK_LOCAL=http://localhost:4310. It listens on
//! 127.0.0.1 only, and forgets everything when it ends. Commands, one per line:
//!
//!   msg <text>       someone else writes in the last conversation opened
//!   burst <n>        n messages there, 50 ms apart
//!   type             someone types there
//!   reply <text>     someone answers in the first thread there is (#general's)
//!   mention <text>   someone mentions you in a public channel that isn't open
//!   dm <text>        someone writes you a direct message, in one that isn't open
//!   event <json>     that event, to everyone: a new task, an invitation…
//!   drop             cuts every socket, without a close frame
//!   down <seconds>   the same, and refuses new ones for that long
//!   quit
//!
//! What it prints never includes a message or the token.

mod apps;
mod assistant;
mod calendar;
mod insights;
mod music;
mod news;
mod notes;
mod sales;
mod skills;
mod tasks;
mod team;
mod vault;

use std::collections::HashMap;
use std::io::{BufRead, Cursor};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::ensure;
use futures::{SinkExt, StreamExt};
use image::{ImageFormat, Rgb, RgbImage};
use reqwest::Url;
use serde_json::{Value, json};
use slack_core::api::{normalize_for_search, search_terms};
use time::OffsetDateTime;
use time::macros::format_description;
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
/// Uploads are kept in memory.
const MAX_FILE: u64 = 30 * 1024 * 1024;
const JSON: &str = "application/json";
const PDF_KEY: &str = "attachments/ch_general/presupuesto";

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
    created: i64,
    last: Option<i64>,
    /// The channel's own messages, oldest first.
    messages: Vec<Value>,
    /// The replies of all its threads, oldest first.
    replies: Vec<Value>,
    /// Per person, the last message they have read.
    reads: Value,
    /// How the sidebar lists it: `priority`, `projectStatus` and the like.
    listed: Value,
}

#[derive(Clone)]
struct File {
    content_type: String,
    bytes: Arc<Vec<u8>>,
}

struct World {
    port: u16,
    channels: Vec<Channel>,
    /// What storage has, by key.
    files: HashMap<String, File>,
    /// Uploads allowed, and the size each was signed for.
    uploads: HashMap<String, u64>,
    /// The conversation whose history was asked for last.
    open: String,
    /// So that not everything is written by the same person.
    turn: usize,
    down_until: Option<Instant>,
    sockets: usize,
    push: broadcast::Sender<Push>,
    apps: Vec<Box<dyn apps::App>>,
}

type Shared = Arc<Mutex<World>>;

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let port: u16 = match std::env::args().nth(1) {
        Some(port) => port.parse()?,
        None => 4310,
    };
    let listener = TcpListener::bind(("127.0.0.1", port)).await?;
    let world: Shared = Arc::new(Mutex::new(World::new(port)));
    println!("fake server on http://localhost:{port}");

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
        "msg" | "reply" | "type" | "mention" | "dm" => {
            println!("{command}");
            let mut world = lock(world);
            match command {
                "msg" => world.someone_writes(rest),
                "reply" => world.someone_replies(rest),
                "type" => world.someone_types(),
                "mention" => world.someone_mentions(rest),
                _ => world.someone_writes_to_me(rest),
            }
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
        "event" => match serde_json::from_str(rest) {
            Ok(event) => lock(world).push_event(event),
            Err(_) => println!("that isn't an event"),
        },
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
        _ => println!("unknown command: the list is at the top of fake_server.rs"),
    }
    true
}

async fn answer(stream: TcpStream, port: u16, world: &Shared) -> anyhow::Result<()> {
    // Only a look: the WebSocket handshake reads the request itself.
    let mut head = [0; 32];
    let read = stream.peek(&mut head).await?;
    let head = String::from_utf8_lossy(&head[..read]);
    if head.split([' ', '?']).nth(1) != Some("/ws") {
        return http(stream, port, world).await;
    }
    let down_until = lock(world).down_until;
    if down_until.is_some_and(|until| Instant::now() < until) {
        println!("socket refused");
        let request = read_request(stream).await?;
        return respond(request.stream, "503 Service Unavailable", JSON, b"{}").await;
    }
    serve(stream, world).await
}

// --- HTTP ------------------------------------------------------------------------

struct Request {
    stream: TcpStream,
    method: String,
    /// Path and query, as they came.
    target: String,
    content_type: String,
    length: u64,
    /// Where to start a file from, for a video or a voice message that is moved.
    from: Option<usize>,
    /// What of the body has already been read.
    body: Vec<u8>,
}

async fn read_request(mut stream: TcpStream) -> anyhow::Result<Request> {
    let mut head = Vec::new();
    let end = loop {
        if let Some(at) = head.windows(4).position(|four| four == b"\r\n\r\n") {
            break at + 4;
        }
        ensure!(head.len() < 64 * 1024, "the request's head is too long");
        ensure!(stream.read_buf(&mut head).await? > 0, "cut");
    };
    let body = head.split_off(end);
    let head = String::from_utf8_lossy(&head);
    let mut lines = head.lines();
    let mut first = lines.next().unwrap_or_default().split(' ');
    let mut request = Request {
        stream,
        method: first.next().unwrap_or_default().to_owned(),
        target: first.next().unwrap_or_default().to_owned(),
        content_type: String::new(),
        length: 0,
        from: None,
        body,
    };
    for (name, value) in lines.filter_map(|line| line.split_once(':')) {
        match name.to_ascii_lowercase().as_str() {
            "content-type" => request.content_type = value.trim().to_owned(),
            "content-length" => request.length = value.trim().parse()?,
            "range" => {
                let from = value.trim().strip_prefix("bytes=");
                let from = from.and_then(|range| range.split('-').next()?.parse().ok());
                request.from = from;
            }
            _ => {}
        }
    }
    Ok(request)
}

async fn http(stream: TcpStream, port: u16, world: &Shared) -> anyhow::Result<()> {
    let request = read_request(stream).await?;
    let path = request.target.split('?').next().unwrap_or_default();
    let parts: Vec<String> = path.split('/').skip(1).map(decode).collect();
    let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
    println!("{} /{}", request.method, parts.first().unwrap_or(&""));
    match (request.method.as_str(), parts.as_slice()) {
        ("GET", ["config.json"]) => {
            let config = json!({
                "wsUrl": format!("ws://127.0.0.1:{port}/ws"),
                "userPoolId": "us-east-1_LOCAL",
                "userPoolClientId": "local",
                "tasksUrl": format!("http://127.0.0.1:{port}/api"),
            });
            respond_json(request.stream, &config).await
        }
        ("PUT", ["files", key @ ..]) => {
            let key = key.join("/");
            upload(request, key, world).await
        }
        ("GET", ["files", key @ ..]) => {
            let file = lock(world).files.get(&key.join("/")).cloned();
            match file {
                Some(file) => match request.from.filter(|&from| from < file.bytes.len()) {
                    Some(from) => {
                        // Up to the end, whatever was asked: the player hangs up when it has enough.
                        let all = file.bytes.len();
                        let range = format!("content-range: bytes {from}-{}/{all}\r\n", all - 1);
                        let status = "206 Partial Content\r\naccept-ranges: bytes\r\n".to_owned();
                        let status = status + range.trim_end();
                        respond(
                            request.stream,
                            &status,
                            &file.content_type,
                            &file.bytes[from..],
                        )
                        .await
                    }
                    None => {
                        let status = "200 OK\r\naccept-ranges: bytes";
                        respond(request.stream, status, &file.content_type, &file.bytes).await
                    }
                },
                None => not_found(request.stream).await,
            }
        }
        ("GET", ["api", "search"]) => {
            let url = Url::parse(&format!("http://localhost{}", request.target))?;
            let query = url.query_pairs().find(|(name, _)| name == "q");
            let query = query.map_or_else(String::new, |(_, value)| value.into_owned());
            let found = lock(world).search(&query);
            respond_json(request.stream, &found).await
        }
        (
            "GET",
            [
                "api",
                "channels",
                channel_id,
                what @ ("pins" | "files" | "links"),
            ],
        ) => {
            let found = lock(world).shared(channel_id, what);
            respond_json(request.stream, &found).await
        }
        ("GET", ["api", "link-preview"]) => {
            let preview = json!({ "preview": {
                "title": "Un informe inventado, con un título que ocupa más de una línea para ver cómo queda",
                "description": "Lo que la página dice de sí misma: dos o tres líneas de texto, con tildes y eñes, para que se vea el corte.",
                "site": "example.com",
            } });
            respond_json(request.stream, &preview).await
        }
        ("POST", ["api", "messages", channel_id, sk, "transcribe"]) => {
            let text = "Hola, te confirmo que mañana a las diez tenemos la reunión. Un saludo.";
            tokio::time::sleep(Duration::from_millis(1200)).await;
            if let Some(message) = lock(world).find(channel_id, sk) {
                message["transcript"] = text.into();
            }
            respond_json(request.stream, &json!({ "transcript": text })).await
        }
        ("POST", ["api", "channels", channel_id, "invites"]) => {
            let said = lock(world).invite_from_outside(channel_id);
            match said {
                Some(said) => respond_json(request.stream, &said).await,
                None => not_found(request.stream).await,
            }
        }
        ("DELETE", ["api", "messages", channel_id, sk]) => {
            let deleted = lock(world).delete(channel_id, sk);
            if deleted {
                respond(request.stream, "204 No Content", JSON, b"").await
            } else {
                not_found(request.stream).await
            }
        }
        (_, ["api", ..]) => {
            let path = parts[1..].iter().map(|part| (*part).to_owned()).collect();
            app(request, path, world).await
        }
        _ => not_found(request.stream).await,
    }
}

/// What the apps answer, and what they tell everyone.
async fn app(mut request: Request, path: Vec<String>, world: &Shared) -> anyhow::Result<()> {
    let rest = request.length.saturating_sub(request.body.len() as u64);
    let mut stream = request.stream;
    (&mut stream)
        .take(rest)
        .read_to_end(&mut request.body)
        .await?;
    let url = Url::parse(&format!("http://localhost{}", request.target))?;
    let body = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
    let path: Vec<&str> = path.iter().map(String::as_str).collect();
    if path.contains(&"import-github") {
        // GitHub takes its time: there is some to leave the page meanwhile.
        tokio::time::sleep(Duration::from_millis(600)).await;
    }
    let call = apps::Call {
        method: &request.method,
        path: &path,
        query: &url.query_pairs().into_owned().collect(),
        body: &body,
        now: now(),
    };
    let reply = {
        let mut world = lock(world);
        let reply = world.apps.iter_mut().find_map(|app| app.answer(&call));
        for event in reply.iter().flat_map(|reply| &reply.events) {
            world.push_event(event.clone());
        }
        reply
    };
    match reply {
        Some(reply) => {
            let status = format!("{} Said", reply.status);
            respond(stream, &status, JSON, reply.body.to_string().as_bytes()).await
        }
        None => {
            println!("nobody answers {} /{}", call.method, path.join("/"));
            not_found(stream).await
        }
    }
}

async fn upload(mut request: Request, key: String, world: &Shared) -> anyhow::Result<()> {
    let signed = lock(world).uploads.get(&key).copied();
    if signed != Some(request.length) {
        return respond(request.stream, "403 Forbidden", JSON, b"{}").await;
    }
    if request.length > MAX_FILE {
        return respond(request.stream, "413 Content Too Large", JSON, b"{}").await;
    }
    let rest = request.length.saturating_sub(request.body.len() as u64);
    let mut stream = request.stream;
    (&mut stream)
        .take(rest)
        .read_to_end(&mut request.body)
        .await?;
    ensure!(request.body.len() as u64 == request.length, "cut");
    let file = File {
        content_type: request.content_type,
        bytes: Arc::new(request.body),
    };
    {
        let mut world = lock(world);
        world.uploads.remove(&key);
        world.files.insert(key, file);
    }
    respond(stream, "200 OK", JSON, b"").await
}

async fn respond_json(stream: TcpStream, body: &Value) -> anyhow::Result<()> {
    respond(stream, "200 OK", JSON, body.to_string().as_bytes()).await
}

async fn not_found(stream: TcpStream) -> anyhow::Result<()> {
    let body = br#"{"message":"The fake server doesn't have that."}"#;
    respond(stream, "404 Not Found", JSON, body).await
}

async fn respond(
    mut stream: TcpStream,
    status: &str,
    content_type: &str,
    body: &[u8],
) -> anyhow::Result<()> {
    let length = body.len();
    let head = format!(
        "HTTP/1.1 {status}\r\ncontent-type: {content_type}\r\ncontent-length: {length}\r\n\
         connection: close\r\n\r\n"
    );
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(body).await?;
    stream.shutdown().await?;
    Ok(())
}

/// Undoes percent-encoding.
fn decode(text: &str) -> String {
    let mut parts = text.split('%');
    let mut bytes = parts.next().unwrap_or_default().as_bytes().to_vec();
    for part in parts {
        let byte = part.get(..2).map(|hex| u8::from_str_radix(hex, 16));
        if let Some(Ok(byte)) = byte {
            bytes.push(byte);
            bytes.extend_from_slice(&part.as_bytes()[2..]);
        } else {
            bytes.push(b'%');
            bytes.extend_from_slice(part.as_bytes());
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

// --- WebSocket ---------------------------------------------------------------------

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

/// Makes `message` a reply in the thread of `parent`: its message id and sort key.
fn hang_from(message: &mut Value, parent_id: &str, parent_sk: &str) {
    let sk = format!("thread#{parent_sk}#{}", text_of(message, "sk"));
    message["sk"] = sk.into();
    message["parentId"] = parent_id.into();
    message["parentSk"] = parent_sk.into();
}

/// What an answer to `original` carries of it.
fn snapshot(original: &Value) -> Value {
    let flat: Vec<&str> = text_of(original, "text").split_whitespace().collect();
    let preview: String = if original["isSecret"] == true {
        "🔒 Secret".into()
    } else {
        flat.join(" ").chars().take(140).collect()
    };
    json!({
        "messageId": original["messageId"],
        "sk": original["sk"],
        "userId": original["userId"],
        "preview": preview,
        "hasAttachments": original["attachments"].as_array().is_some_and(|all| !all.is_empty()),
    })
}

/// An event about a message, with what any of them says.
fn event_of(kind: &str, message: &Value) -> Value {
    json!({
        "type": kind,
        "channelId": message["channelId"],
        "sk": message["sk"],
        "messageId": message["messageId"],
    })
}

fn error(code: &str, request_id: &Value) -> Vec<Value> {
    vec![json!({ "type": "error", "code": code, "requestId": request_id })]
}

impl Channel {
    fn find(&mut self, sk: &str) -> Option<&mut Value> {
        let mut all = self.messages.iter_mut().chain(self.replies.iter_mut());
        all.find(|message| text_of(message, "sk") == sk)
    }

    /// Counts a thread's replies again, notes it in its first message and says so.
    fn recount(&mut self, parent_sk: &str) -> Option<Value> {
        let mut people: Vec<Value> = Vec::new();
        let mut count = 0_u64;
        let mut last = Value::Null;
        for reply in &self.replies {
            if text_of(reply, "parentSk") == parent_sk {
                count += 1;
                last = reply["createdAt"].clone();
                people.retain(|person| *person != reply["userId"]);
                people.push(reply["userId"].clone());
            }
        }
        let people = people.split_off(people.len().saturating_sub(5));
        let parent = self.find(parent_sk)?;
        let mut event = event_of("message.thread_updated", parent);
        for changed in [parent, &mut event] {
            changed["replyCount"] = count.into();
            changed["replyUserIds"] = people.clone().into();
            changed["lastReplyAt"] = last.clone();
        }
        Some(event)
    }

    fn unread(&self) -> usize {
        let me = user_id(ME);
        let read = text_of(&self.reads[&me], "sk");
        let unread = self
            .messages
            .iter()
            .rev()
            .take_while(|message| text_of(message, "sk") > read)
            .filter(|message| text_of(message, "userId") != me);
        // The server stops counting there too.
        unread.count().min(100)
    }

    fn row(&self) -> Value {
        let mut row = self.listed.clone();
        for (field, value) in json!({
            "channelId": self.id,
            "name": self.name,
            "type": self.kind,
            "createdBy": user_id(1),
            "createdAt": self.created,
            "reads": self.reads,
            "slug": self.id,
            "pinCount": self.messages.iter().filter(|m| !m["pinnedAt"].is_null()).count(),
        })
        .as_object()
        .into_iter()
        .flatten()
        {
            row[field] = value.clone();
        }
        if let Some(last) = self.last {
            row["lastMessageAt"] = last.into();
        }
        if let Some(peer) = self.peer {
            row["members"] = json!([user_id(ME), user_id(peer)]);
        } else {
            if row["topic"].is_null() {
                row["topic"] = "Todo lo del proyecto, aquí".into();
            }
            if self.kind == "private" && row["members"].is_null() {
                // All but the last person, who is from outside.
                row["members"] = (0..PEOPLE.len() - 1).map(user_id).collect();
            }
        }
        row
    }
}

impl World {
    /// Whoever is invited turns out to be the last person of the list.
    fn invite_from_outside(&mut self, channel_id: &str) -> Option<Value> {
        let guest = user_id(PEOPLE.len() - 1);
        let channel = self.channel(channel_id)?;
        let mut members = channel.row()["members"].clone();
        if let Some(members) = members.as_array_mut() {
            members.retain(|id| *id != guest);
            members.push(guest.clone().into());
        }
        channel.listed["members"] = members;
        let row = channel.row();
        self.push_event(json!({ "type": "channel.updated", "channel": row }));
        Some(json!({ "channel": row,
            "invited": { "userId": guest, "role": "guest", "created": true } }))
    }

    fn new(port: u16) -> Self {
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
            created: started - 90 * DAY + c as i64,
            last: None,
            messages: Vec::new(),
            replies: Vec::new(),
            reads: json!({}),
            listed: match c {
                2 => json!({ "priority": c, "isProject": true,
                    "linkedBoardId": tasks::board_id(1) }),
                1 | 3 => json!({ "priority": c }),
                7 | 10 | 11 | 13 | 16 => {
                    json!({ "projectStatus": "standby", "isProject": c % 2 == 1 })
                }
                12 => json!({ "projectStatus": "completed" }),
                5 | 8 => json!({ "whatsapp": {
                    "waId": "593990000001", "phoneNumberId": "1", "name": "Rocío Vélez",
                    "lastInboundAt": started - if c == 5 { 2 } else { 30 } * 60 * MINUTE } }),
                23 => json!({ "archived": true }),
                _ => json!({}),
            },
        });
        // The last two have no DM yet: opening one creates it.
        let dms = (1..PEOPLE.len() - 2).map(|peer| new_dm(peer, started - 60 * DAY));
        let mut channels: Vec<Channel> = channels.chain(dms).collect();

        let mut files = HashMap::new();
        files.insert(PDF_KEY.to_owned(), pdf());
        for (c, channel) in channels.iter_mut().enumerate() {
            let base = started - (4 + 55 * c as i64) * MINUTE;
            channel.last = Some(base);
            let messages = (0..OLD).map(|n| old_message(channel, c, n, base, started));
            channel.messages = messages.collect();
            // What each person has read: everything, or all but the last few.
            let mut read = |person: usize, unread: usize| {
                let last = &channel.messages[OLD - 1 - unread];
                channel.reads[user_id(person)] =
                    json!({ "sk": last["sk"], "at": last["createdAt"] });
            };
            read(ME, first_unread(c));
            match channel.peer {
                Some(peer) => read(peer, peer % 3),
                None => {
                    read(1, 0);
                    read(2, 4);
                }
            }
        }
        fill_general(&mut channels[0], &mut files);
        Self {
            port,
            channels,
            files,
            uploads: HashMap::new(),
            open: "ch_general".into(),
            turn: 0,
            down_until: None,
            sockets: 0,
            push: broadcast::channel(1024).0,
            apps: apps::all(started),
        }
    }

    fn push(&self, push: Push) {
        // It fails when nobody is connected, and that's fine.
        let _ = self.push.send(push);
    }

    fn push_event(&self, event: Value) {
        self.push(Push::Event(event.to_string()));
    }

    fn channel(&mut self, channel_id: &str) -> Option<&mut Channel> {
        self.channels.iter_mut().find(|it| it.id == channel_id)
    }

    fn find(&mut self, channel_id: &str, sk: &str) -> Option<&mut Value> {
        self.channel(channel_id)?.find(sk)
    }

    /// A channel's pins, files or links, the newest first.
    fn shared(&mut self, channel_id: &str, what: &str) -> Value {
        let Some(channel) = self.channel(channel_id) else {
            return json!({});
        };
        let from = |message: &Value| {
            json!({ "channelId": channel_id, "messageId": message["messageId"],
                "messageSk": message["sk"], "userId": message["userId"],
                "createdAt": message["createdAt"] })
        };
        let mut found = Vec::new();
        for message in channel.messages.iter().rev() {
            match what {
                "pins" if !message["pinnedAt"].is_null() => found.push(message.clone()),
                "files" => {
                    for file in message["attachments"].as_array().into_iter().flatten() {
                        let mut row = from(message);
                        row["attachment"] = file.clone();
                        found.push(row);
                    }
                }
                "links" => {
                    let words = text_of(message, "text").split_whitespace();
                    for link in words.filter(|word| word.starts_with("https://")) {
                        let mut row = from(message);
                        row["url"] = link.into();
                        row["domain"] = link[8..].split('/').next().into();
                        row["snippet"] = message["text"].clone();
                        found.push(row);
                    }
                }
                _ => {}
            }
        }
        let name = if what == "pins" { "messages" } else { what };
        json!({ name: found, "nextCursor": null })
    }

    /// The events for whoever sent `frame`; the ones for everybody are pushed.
    fn reply(&mut self, frame: &str) -> Vec<Value> {
        let Ok(frame) = serde_json::from_str::<Value>(frame) else {
            return Vec::new();
        };
        let channel_id = text_of(&frame, "channelId");
        let op = text_of(&frame, "op");
        match (text_of(&frame, "action"), op) {
            ("channel", "list") => vec![self.channel_list()],
            ("channel", "dm") => self.open_dm(&frame),
            ("channel", "update") => {
                let channel = self.channels.iter_mut().find(|c| c.id == channel_id);
                let Some(channel) = channel else {
                    return error("CHANNEL_NOT_FOUND", &Value::Null);
                };
                for field in [
                    "priority",
                    "projectStatus",
                    "marketing",
                    "informational",
                    "topic",
                    "description",
                    "archived",
                    "isProject",
                ] {
                    if let Some(value) = frame.get(field) {
                        channel.listed[field] = value.clone();
                    }
                }
                if let Some(board) = board_asked(&frame) {
                    channel.listed["linkedBoardId"] = board;
                }
                if let Some(name) = frame["name"].as_str() {
                    channel.name = name.to_owned();
                }
                vec![json!({ "type": "channel.updated", "channel": channel.row() })]
            }
            ("channel", "create") => {
                let mut channel = new_dm(1, now());
                channel.id = format!("ch_new{}", self.channels.len());
                channel.name = text_of(&frame, "name").to_owned();
                channel.kind = match text_of(&frame, "visibility") {
                    "public" => "public",
                    _ => "private",
                };
                channel.peer = None;
                channel.listed = json!({ "createdBy": user_id(ME), "members": [user_id(ME)],
                    "isProject": frame["isProject"] == true });
                if let Some(board) = board_asked(&frame) {
                    channel.listed["linkedBoardId"] = board;
                }
                let row = channel.row();
                self.channels.push(channel);
                vec![json!({ "type": "channel.created", "channel": row,
                    "requestId": frame["requestId"] })]
            }
            ("channel", "invite" | "remove") => {
                let Some(channel) = self.channel(channel_id) else {
                    return error("CHANNEL_NOT_FOUND", &Value::Null);
                };
                let mut members = channel.row()["members"].clone();
                let gone = frame["userId"].clone();
                if let Some(members) = members.as_array_mut() {
                    members.extend(frame["userIds"].as_array().into_iter().flatten().cloned());
                    members.retain(|id| *id != gone);
                }
                channel.listed["members"] = members;
                vec![json!({ "type": "channel.updated", "channel": channel.row() })]
            }
            ("channel", "delete") => {
                self.channels.retain(|channel| channel.id != channel_id);
                vec![json!({ "type": "channel.deleted", "channelId": channel_id })]
            }
            ("user", "list") => vec![user_list(), self.user_prefs()],
            ("user", "update") => vec![json!({ "type": "user.updated", "user": {
                "userId": user_id(ME), "email": "persona0@example.test",
                "displayName": frame["displayName"], "role": "admin", "updatedAt": now(),
            } })],
            ("history", _) => {
                if frame["thread"].is_null() {
                    self.open = channel_id.into();
                }
                vec![self.history(channel_id, &frame)]
            }
            ("message", _) => {
                self.write(channel_id, ME, &frame);
                Vec::new()
            }
            ("read", _) => {
                self.read(channel_id, text_of(&frame, "sk"));
                Vec::new()
            }
            ("react" | "edit" | "pin", _) => self.change(channel_id, &frame),
            ("presign", _) => self.presign(channel_id, &frame),
            ("ping", _) if frame["probe"] == true => vec![json!({ "type": "pong" })],
            // `typing` too: nobody else is here to see it.
            _ => Vec::new(),
        }
    }

    fn channel_list(&self) -> Value {
        let channels: Vec<Value> = self.channels.iter().map(Channel::row).collect();
        let unread = self.channels.iter().map(|it| (it.id.as_str(), it.unread()));
        let unread: HashMap<&str, usize> = unread.collect();
        json!({ "type": "channel.list", "channels": channels, "unread": unread })
    }

    fn user_prefs(&self) -> Value {
        let pinned = &self.channels[CHANNELS.len()].id;
        json!({ "type": "user.prefs", "pinned": [pinned], "channelOrder": [] })
    }

    fn open_dm(&mut self, frame: &Value) -> Vec<Value> {
        let wanted = text_of(frame, "withUserId");
        let Some(peer) = (0..PEOPLE.len()).find(|person| user_id(*person) == wanted) else {
            return error("USER_NOT_FOUND", &frame["requestId"]);
        };
        let dm = new_dm(peer, now());
        let id = dm.id.clone();
        if self.channel(&id).is_none() {
            self.channels.push(dm);
        }
        vec![
            self.channel_list(),
            json!({
                "type": "channel.dm_opened",
                "channelId": id,
                "requestId": frame["requestId"],
            }),
        ]
    }

    /// A page of a channel's messages, read backwards, or of a thread's replies, read
    /// forwards. The cursor is the sort key of the last one read.
    fn history(&self, channel_id: &str, frame: &Value) -> Value {
        let cursor = frame["cursor"].as_str();
        let thread = &frame["thread"];
        let parent = thread["sk"].as_str();
        let channel = self.channels.iter().find(|it| it.id == channel_id);
        let all = channel.map(|it| match parent {
            Some(_) => &it.replies,
            None => &it.messages,
        });
        let mut page: Vec<&Value> = all
            .into_iter()
            .flatten()
            .filter(|it| it["parentSk"].as_str() == parent)
            .filter(|it| {
                let sk = text_of(it, "sk");
                cursor.is_none_or(|cursor| {
                    if parent.is_some() {
                        sk > cursor
                    } else {
                        sk < cursor
                    }
                })
            })
            .collect();
        let left = page.len().saturating_sub(PAGE);
        let last_read = if parent.is_some() {
            page.truncate(PAGE);
            page.last()
        } else {
            page.drain(..left);
            page.first()
        };
        let next = last_read.filter(|_| left > 0).map(|it| &it["sk"]);
        let items: Vec<Value> = page.iter().map(|it| self.signed(it)).collect();
        let mut event = json!({
            "type": "history.page",
            "channelId": channel_id,
            "items": items,
            "nextCursor": next,
        });
        if parent.is_some() {
            event["thread"] = thread.clone();
        }
        event
    }

    fn read(&mut self, channel_id: &str, sk: &str) {
        let me = user_id(ME);
        let Some(channel) = self.channel(channel_id) else {
            return;
        };
        if text_of(&channel.reads[&me], "sk") >= sk {
            return;
        }
        let at = now();
        channel.reads[&me] = json!({ "sk": sk, "at": at });
        self.push_event(json!({
            "type": "channel.read",
            "channelId": channel_id,
            "userId": me,
            "sk": sk,
            "at": at,
        }));
    }

    /// `react`, `edit` and `pin`.
    fn change(&mut self, channel_id: &str, frame: &Value) -> Vec<Value> {
        let me = user_id(ME);
        let Some(message) = self.find(channel_id, text_of(frame, "sk")) else {
            return error("MESSAGE_NOT_FOUND", &Value::Null);
        };
        let event = match text_of(frame, "action") {
            "react" => {
                let emoji = text_of(frame, "emoji");
                let people = message["reactions"][emoji].as_array();
                let mut people = people.cloned().unwrap_or_default();
                people.retain(|person| person.as_str() != Some(me.as_str()));
                if text_of(frame, "op") == "add" {
                    people.push(me.into());
                }
                let nobody = people.is_empty();
                message["reactions"][emoji] = people.into();
                if nobody && let Some(all) = message["reactions"].as_object_mut() {
                    all.remove(emoji);
                }
                let mut event = event_of("message.reaction", message);
                event["reactions"] = message["reactions"].clone();
                event
            }
            "edit" => {
                if text_of(message, "userId") != me {
                    return error("FORBIDDEN", &Value::Null);
                }
                let mut event = event_of("message.updated", message);
                for changed in [message, &mut event] {
                    changed["text"] = frame["text"].clone();
                    changed["isEdited"] = true.into();
                    changed["editedAt"] = now().into();
                }
                event
            }
            _ => {
                let mut event = event_of("message.pinned", message);
                if frame["pinned"] == true {
                    for changed in [message, &mut event] {
                        changed["pinnedAt"] = now().into();
                        changed["pinnedBy"] = me.clone().into();
                    }
                } else if let Some(fields) = message.as_object_mut() {
                    fields.remove("pinnedAt");
                    fields.remove("pinnedBy");
                }
                let messages = self.channel(channel_id).map(|it| &it.messages);
                let pinned = messages.into_iter().flatten();
                let pinned = pinned.filter(|it| !it["pinnedAt"].is_null());
                event["pinCount"] = pinned.count().into();
                event
            }
        };
        self.push_event(event);
        Vec::new()
    }

    fn presign(&mut self, channel_id: &str, frame: &Value) -> Vec<Value> {
        let key = if text_of(frame, "op") == "put" {
            let key = format!("attachments/{channel_id}/{}", Ulid::new());
            let size = frame["size"].as_u64().unwrap_or(0);
            self.uploads.insert(key.clone(), size);
            key
        } else {
            let key = text_of(frame, "key").to_owned();
            if !self.files.contains_key(&key) {
                return error("FILE_NOT_FOUND", &frame["requestId"]);
            }
            key
        };
        vec![json!({
            "type": "presign.result",
            "url": self.url(&key),
            "key": key,
            "requestId": frame["requestId"],
        })]
    }

    /// Dated like S3's, though nothing here is signed or expires.
    fn url(&self, key: &str) -> String {
        let port = self.port;
        let format = format_description!("[year][month][day]T[hour][minute][second]Z");
        let date = OffsetDateTime::now_utc().format(format).unwrap();
        format!("http://127.0.0.1:{port}/files/{key}?X-Amz-Date={date}&X-Amz-Expires=10800")
    }

    /// A message as it goes out: with the URLs of its files.
    fn signed(&self, message: &Value) -> Value {
        let mut message = message.clone();
        for file in message["attachments"].as_array_mut().into_iter().flatten() {
            for (key, url) in [("key", "url"), ("thumbKey", "thumbUrl")] {
                let signed = file[key].as_str().map(|key| self.url(key));
                if let Some(signed) = signed {
                    file[url] = signed.into();
                }
            }
        }
        message
    }

    /// Someone who isn't the signed-in person: the other one, in a DM.
    fn someone(&mut self, channel_id: &str) -> usize {
        self.turn += 1;
        let other = 1 + self.turn / 3 % (PEOPLE.len() - 1);
        let peer = self.channel(channel_id).and_then(|it| it.peer);
        peer.unwrap_or(other)
    }

    fn someone_writes(&mut self, text: &str) {
        let channel_id = self.open.clone();
        let author = self.someone(&channel_id);
        self.write(&channel_id, author, &json!({ "text": text }));
    }

    /// In the first thread there is.
    fn someone_replies(&mut self, text: &str) {
        let mut all = self.channels.iter().flat_map(|it| &it.messages);
        let Some(parent) = all.find(|it| it["replyCount"].as_u64() > Some(0)) else {
            return;
        };
        let channel_id = text_of(parent, "channelId").to_owned();
        let thread = json!({ "messageId": parent["messageId"], "sk": parent["sk"] });
        let author = self.someone(&channel_id);
        self.write(
            &channel_id,
            author,
            &json!({ "text": text, "thread": thread }),
        );
    }

    fn someone_types(&mut self) {
        let channel_id = self.open.clone();
        let author = self.someone(&channel_id);
        self.push_event(json!({
            "type": "user.typing",
            "channelId": channel_id,
            "userId": user_id(author),
        }));
    }

    /// In a public channel that isn't open.
    fn someone_mentions(&mut self, text: &str) {
        let mut others = self.channels.iter().skip(1);
        let other = others.find(|it| it.kind == "public" && it.id != self.open);
        let Some(channel_id) = other.map(|it| it.id.clone()) else {
            return;
        };
        let author = self.someone(&channel_id);
        let text = format!("@{} {text}", PEOPLE[ME]);
        self.write(&channel_id, author, &json!({ "text": text }));
    }

    /// In a direct message that isn't open.
    fn someone_writes_to_me(&mut self, text: &str) {
        let mut dms = self.channels.iter().filter(|it| it.peer.is_some());
        let dm = dms.find(|it| it.id != self.open).map(|it| it.id.clone());
        if let Some(channel_id) = dm {
            let author = self.someone(&channel_id);
            self.write(&channel_id, author, &json!({ "text": text }));
        }
    }

    /// `sent`: the `message` action, or the part of it that matters.
    fn write(&mut self, channel_id: &str, author: usize, sent: &Value) {
        let client_id = sent["clientId"].as_str();
        let Some(channel) = self.channel(channel_id) else {
            return;
        };
        let mut all = channel.messages.iter().chain(&channel.replies);
        let known = all.find(|it| client_id.is_some() && it["clientId"].as_str() == client_id);
        // A retry of a message it already has: said again, not written again.
        if let Some(message) = known.cloned() {
            return self.push_new(&message);
        }

        let id = Ulid::new().to_string();
        let at = now();
        let mut message = message(channel_id, &id, author, at, text_of(sent, "text"));
        message["clientId"] = client_id.unwrap_or(&id).into();
        if sent["attachments"].is_array() {
            message["attachments"] = sent["attachments"].clone();
        }
        if sent["isSecret"] == true {
            message["isSecret"] = true.into();
            message["expiresAt"] = ((at + DAY) / 1000).into();
        }
        if let Some(original) = channel.find(text_of(&sent["replyTo"], "sk")) {
            message["replyTo"] = snapshot(original);
        }
        channel.last = Some(at);
        let parent = &sent["thread"];
        let parent_sk = text_of(parent, "sk");
        if parent.is_null() {
            channel.messages.push(message.clone());
        } else {
            hang_from(&mut message, text_of(parent, "messageId"), parent_sk);
            channel.replies.push(message.clone());
        }
        // `None` too when it isn't a reply: no message has an empty sort key.
        let counted = channel.recount(parent_sk);
        self.push_new(&message);
        if let Some(event) = counted {
            self.push_event(event);
        }
    }

    fn push_new(&self, message: &Value) {
        self.push_event(json!({
            "type": "message.new",
            "clientId": message["clientId"],
            "message": self.signed(message),
        }));
    }

    /// `false`: there is no such message.
    fn delete(&mut self, channel_id: &str, sk: &str) -> bool {
        let Some(channel) = self.channel(channel_id) else {
            return false;
        };
        let Some(message) = channel.find(sk) else {
            return false;
        };
        if message["replyCount"].as_u64() > Some(0) {
            // It stays, empty, so that its thread can be reached.
            let mut event = event_of("message.updated", message);
            for changed in [&mut *message, &mut event] {
                changed["text"] = "".into();
                changed["deletedAt"] = now().into();
            }
            message["attachments"] = json!([]);
            message["reactions"] = json!({});
            self.push_event(event);
            return true;
        }
        let mut event = event_of("message.deleted", message);
        let parent_sk = message["parentSk"].as_str().map(str::to_owned);
        channel.messages.retain(|it| text_of(it, "sk") != sk);
        channel.replies.retain(|it| text_of(it, "sk") != sk);
        let mut counted = None;
        if let Some(parent_sk) = parent_sk {
            counted = channel.recount(&parent_sk);
            event["parentSk"] = parent_sk.into();
        }
        self.push_event(event);
        if let Some(event) = counted {
            self.push_event(event);
        }
        true
    }

    /// The answer of `GET /search`: the newest 50 messages with every word.
    fn search(&self, query: &str) -> Value {
        let terms = search_terms(query);
        let mut found: Vec<Value> = Vec::new();
        if !terms.is_empty() {
            let channels = self.channels.iter();
            for message in channels.flat_map(|it| it.messages.iter().chain(&it.replies)) {
                if let Some(snippet) = matching(message, &terms) {
                    let mut result = json!({ "snippet": snippet });
                    for field in ["channelId", "messageId", "sk", "userId", "createdAt"] {
                        result[field] = message[field].clone();
                    }
                    if message["parentSk"].is_string() {
                        result["parentSk"] = message["parentSk"].clone();
                    }
                    found.push(result);
                }
            }
        }
        found.sort_by_key(|result| -result["createdAt"].as_i64().unwrap_or(0));
        let truncated = found.len() > PAGE;
        found.truncate(PAGE);
        json!({ "results": found, "terms": terms, "truncated": truncated })
    }
}

/// The part of a message where the words searched for are, if it has them all.
fn matching(message: &Value, terms: &[String]) -> Option<Value> {
    if message["isSecret"] == true || !message["deletedAt"].is_null() {
        return None;
    }
    let mut text = text_of(message, "text").to_owned();
    for file in message["attachments"].as_array().into_iter().flatten() {
        text.push(' ');
        text.push_str(text_of(file, "name"));
    }
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let chars: Vec<char> = flat.chars().collect();
    let mut words: Vec<(usize, usize, String)> = Vec::new();
    let mut at = 0;
    for run in chars.chunk_by(|a, b| a.is_alphanumeric() == b.is_alphanumeric()) {
        let word = normalize_for_search(&run.iter().collect::<String>());
        words.push((at, at + run.len(), word));
        at += run.len();
    }
    let has = |term: &String| words.iter().any(|it| it.2.starts_with(term.as_str()));
    if !terms.iter().all(has) {
        return None;
    }
    words.retain(|it| terms.iter().any(|term| it.2.starts_with(term.as_str())));

    // Some 160 characters around the first one.
    let from = words.first().map_or(0, |it| it.0.saturating_sub(50));
    let to = (from + 160).min(chars.len());
    let before = if from > 0 { "…" } else { "" };
    let after = if to < chars.len() { "…" } else { "" };
    let shown: String = chars[from..to].iter().collect();
    // Counted as JavaScript does: an emoji takes two or more.
    let units = |end: usize| {
        let shown = chars[from..end].iter().map(|c| c.len_utf16());
        before.chars().count() + shown.sum::<usize>()
    };
    let inside = words.iter().filter(|it| it.1 <= to);
    let highlights: Vec<[usize; 2]> = inside.map(|it| [units(it.0), units(it.1)]).collect();
    Some(json!({ "text": format!("{before}{shown}{after}"), "highlights": highlights }))
}

fn new_dm(peer: usize, created: i64) -> Channel {
    // `ME` has the lowest id, and a DM's id has its two people in order.
    let id = format!("dm_{}_{}", user_id(ME), user_id(peer));
    Channel {
        name: id.clone(),
        id,
        kind: "dm",
        peer: Some(peer),
        created,
        last: None,
        messages: Vec::new(),
        replies: Vec::new(),
        reads: json!({}),
        listed: json!({}),
    }
}

/// How many of the messages a channel starts with are still unread.
fn first_unread(c: usize) -> usize {
    match c {
        1 => 5,
        _ if c % 4 == 1 => 3,
        _ => 0,
    }
}

/// The board that a channel is given, or none if it stops being a project. A new one is the
/// second there is.
fn board_asked(frame: &Value) -> Option<Value> {
    if frame["isProject"] == false {
        return Some(Value::Null);
    }
    match frame["board"]["mode"].as_str()? {
        "link" => Some(frame["board"]["boardId"].clone()),
        _ => Some(tasks::board_id(1).into()),
    }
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
                "role": match person {
                    // With FAKE_MEMBER, what someone who is no admin sees.
                    ME if std::env::var_os("FAKE_MEMBER").is_some() => "member",
                    0..3 => "admin",
                    _ if person == PEOPLE.len() - 1 => "guest",
                    _ => "member",
                },
                "updatedAt": 0,
            })
        })
        .collect();
    let online: Vec<String> = (0..8).map(user_id).collect();
    json!({ "type": "user.list", "users": users, "online": online })
}

// --- What there is at the start -------------------------------------------------------

/// The `n`th of the messages a channel starts with, 0 the oldest. The last page
/// has one of each kind.
fn old_message(channel: &Channel, c: usize, n: usize, base: i64, started: i64) -> Value {
    let back = OLD - 1 - n;
    // 17 minutes apart: the three pages span a couple of days.
    let at = base - back as i64 * 17 * MINUTE;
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
            let original = old_message(channel, c, n - 3, base, started);
            message["text"] = "Sí, eso mismo quería decir yo.".into();
            message["replyTo"] = snapshot(&original);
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
                "key": PDF_KEY,
                "name": "Presupuesto del año 2027.pdf",
                "size": pdf().bytes.len(),
                "contentType": "application/pdf",
            }]);
        }
        16 => message["text"] = long_text().into(),
        _ => {}
    }
    message
}

/// #general also has a thread, pictures and a voice message.
fn fill_general(general: &mut Channel, files: &mut HashMap<String, File>) {
    let parent = general.messages[OLD - 1 - 2].clone();
    let (parent_id, parent_sk) = (text_of(&parent, "messageId"), text_of(&parent, "sk"));
    let written = parent["createdAt"].as_i64().unwrap_or(0);
    let replies = [
        (3, "Yo creo que sí, pero déjame confirmarlo con el equipo."),
        (4, "Confirmado ✅ lo tenemos para el miércoles."),
        (ME, "¡Genial! ¿Incluye también la versión en español?"),
        (3, "Sí, y con todas las tildes: á, é, í, ó, ú, ü y ñ."),
        (6, "Perfecto. Lo apunto en el **plan de la semana**."),
        (4, "Gracias 🙌"),
    ];
    for (n, (author, text)) in replies.into_iter().enumerate() {
        let at = written + (n as i64 + 1) * 3 * MINUTE;
        let id = format!("01KR{n:022}");
        let mut reply = message(&general.id, &id, author, at, text);
        hang_from(&mut reply, parent_id, parent_sk);
        if n == 1 {
            reply["reactions"] = json!({ "🎉": [user_id(ME), user_id(3)] });
        }
        general.replies.push(reply);
    }
    general.recount(parent_sk);

    let mut add = |name: &str, content_type: &str, bytes: Vec<u8>| {
        let key = format!("attachments/ch_general/inventado-{}", files.len());
        let size = bytes.len();
        let file = File {
            content_type: content_type.to_owned(),
            bytes: Arc::new(bytes),
        };
        files.insert(key.clone(), file);
        json!({ "key": key, "name": name, "size": size, "contentType": content_type })
    };
    // Each picture has the size of what the list shows: its smaller copy.
    let mut photo = |name: &str, size: (u32, u32), small: (u32, u32), tint: u8| {
        let mut file = add(name, "image/png", picture(size, tint));
        let copy = add(name, "image/png", picture(small, tint));
        file["thumbKey"] = copy["key"].clone();
        file["width"] = small.0.into();
        file["height"] = small.1.into();
        file
    };
    let wide = photo("Atardecer en la montaña.png", (1600, 900), (640, 360), 40);
    let tall = photo("Señal.png", (900, 1400), (360, 560), 200);
    let strip = photo("Panorámica.png", (1500, 500), (640, 213), 120);
    let mut voice = add("Mensaje de voz.wav", "audio/wav", tone(6));
    voice["durationMs"] = 6000.into();

    let samples = [
        (18, "Así quedó la portada, ¿qué os parece?", json!([wide])),
        (20, "Dos opciones más:", json!([tall, strip])),
        (22, "", json!([voice])),
    ];
    for (back, text, attachments) in samples {
        let message = &mut general.messages[OLD - 1 - back];
        message["text"] = text.into();
        message["attachments"] = attachments;
    }

    // Files of this computer, to look at how each kind is shown.
    if let Some(folder) = std::env::var_os("FAKE_FILES") {
        let found = std::fs::read_dir(folder).into_iter().flatten().flatten();
        let shown = found.filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let kind = match name.rsplit('.').next()? {
                "mp4" => "video/mp4",
                "pdf" => "application/pdf",
                "md" => "text/markdown",
                "csv" => "text/csv",
                // As a browser records it: the file doesn't say how long it is.
                "webm" => "audio/webm",
                _ => "application/octet-stream",
            };
            Some(add(&name, kind, std::fs::read(entry.path()).ok()?))
        });
        let mut shown: Vec<Value> = shown.collect();
        for file in shown
            .iter_mut()
            .filter(|it| it["contentType"] == "audio/webm")
        {
            file["durationMs"] = 14_000.into();
        }
        general.messages[OLD - 1 - 1]["text"] = "De todo un poco:".into();
        general.messages[OLD - 1 - 1]["attachments"] = shown.into();
    }

    // The cards, a link with its page and a video.
    let soon = now() + 3 * MINUTE;
    let cards = [
        (
            14,
            "meeting",
            json!({ "eventId": "ev1", "title": "Revisión del diseño",
            "description": "Repasar la portada y los colores.", "allDay": false,
            "startAt": soon, "endAt": soon + 30 * MINUTE, "participants": [] }),
        ),
        (
            12,
            "aiNotes",
            json!({ "callId": "c1", "status": "ready", "startedAt": 0,
            "endedAt": 25 * MINUTE, "participants": [], "title": "Reunión del lunes",
            "summary": "## Resumen\n- La portada queda aprobada\n- Falta el **presupuesto**" }),
        ),
        (
            10,
            "vault",
            json!({ "secretId": "s1", "name": "Servidor de pruebas",
            "username": "persona0" }),
        ),
    ];
    for (back, field, card) in cards {
        let message = &mut general.messages[OLD - 1 - back];
        message["kind"] = if field == "aiNotes" {
            "ai_notes"
        } else {
            field
        }
        .into();
        message["text"] = "Una tarjeta".into();
        message[field] = card;
    }
    let video = "Mirad esto: https://www.youtube.com/watch?v=jNQXAC9IVRw";
    general.messages[OLD - 1 - 7]["text"] = video.into();
    general.messages[OLD - 1 - 5]["text"] = "El informe: https://example.com/informe/2026".into();
}

/// A gradient with rings, so that a wrong scale or crop shows.
fn picture((width, height): (u32, u32), tint: u8) -> Vec<u8> {
    let image = RgbImage::from_fn(width, height, |x, y| {
        let (u, v) = (x * 255 / width, y * 255 / height);
        let (dx, dy) = (u.abs_diff(128), v.abs_diff(128));
        let ring = (dx * dx + dy * dy) / 1200 % 2 * 24;
        Rgb([u as u8, (v * 3 / 4 + ring) as u8, tint])
    });
    let mut png = Cursor::new(Vec::new());
    image.write_to(&mut png, ImageFormat::Png).unwrap();
    png.into_inner()
}

/// A WAV that goes up and down between two notes, a second each.
fn tone(seconds: u32) -> Vec<u8> {
    const RATE: u32 = 16_000;
    let size = seconds * RATE * 2;
    let mut wav = Vec::with_capacity(44 + size as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + size).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    // Its length; PCM, one channel; samples and bytes per second; 2 bytes each, 16 bits.
    for field in [16, 1 | 1 << 16, RATE, RATE * 2, 2 | 16 << 16] {
        wav.extend_from_slice(&field.to_le_bytes());
    }
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&size.to_le_bytes());
    for n in 0..seconds * RATE {
        let note = if n / RATE % 2 == 0 { 440. } else { 554.4 };
        let second = (n % RATE) as f32 / RATE as f32;
        // Each note fades in and out: no clicks.
        let volume = (second * std::f32::consts::PI).sin() * 6000.;
        let sample = (second * note * std::f32::consts::TAU).sin() * volume;
        wav.extend_from_slice(&(sample as i16).to_le_bytes());
    }
    wav
}

/// One empty page.
fn pdf() -> File {
    let text = "%PDF-1.4\n\
        1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n\
        2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n\
        3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 595 842]>>endobj\n\
        trailer<</Root 1 0 R>>\n%%EOF\n";
    File {
        content_type: "application/pdf".into(),
        bytes: Arc::new(text.into()),
    }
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
