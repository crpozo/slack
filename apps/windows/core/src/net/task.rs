//! The task behind [`Connection`](super::Connection): connects, serves the
//! socket until it's lost, waits and connects again. Mirrors `ws.ts` and
//! `heartbeat.ts` of the web app.
//!
//! Idle, it is one socket read and one timer (the next heartbeat).

use std::borrow::Cow;
use std::future::Future;
use std::pin::pin;
use std::sync::Arc;
use std::time::Duration;

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender};
use futures::{SinkExt, StreamExt};
use reqwest::Url;
use serde::Deserialize;
use tokio::net::TcpStream;
use tokio::time::{Instant, sleep, sleep_until, timeout};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::{Error, Message, Utf8Bytes};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async_with_config};

use super::{Status, Update};
use crate::model::{ClientAction, ServerEvent};
use crate::session::{TokenError, TokenSource};

/// API Gateway closes a WebSocket idle for 10 minutes, and the server forgets
/// that the person is active after 4.
const HEARTBEAT: Duration = Duration::from_secs(3 * 60);
/// How long a probed socket may stay silent, or a write take, before it's dead.
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_BACKOFF_MS: u64 = 30_000;
/// API Gateway's own limit is 128 KB; this one only stops nonsense.
const MAX_FRAME: usize = 1024 * 1024;

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

pub(super) enum Command {
    Send(ClientAction),
    Raw(String),
    Mirror(bool),
    Active(bool),
}

struct Queued {
    key: String,
    frame: Utf8Bytes,
}

/// Why a socket is no longer served.
enum Lost {
    /// Closed or cut: reconnect after a pause.
    Closed,
    /// It looked open but nothing came through it: reconnect at once.
    Silent,
    /// The interface dropped its `Connection`.
    Dropped,
}

pub(super) struct Task {
    ws_url: String,
    tokens: Arc<dyn TokenSource>,
    commands: UnboundedReceiver<Command>,
    updates: UnboundedSender<Update>,
    status: Status,
    active: bool,
    /// Every frame is also wanted as it came.
    mirror: bool,
    /// Frames sent as they are, to give each its own place in the queue.
    raw: u64,
    /// Frames waiting for the socket, one per `ClientAction::queue_key`.
    queue: Vec<Queued>,
}

impl Task {
    pub(super) fn new(
        ws_url: String,
        tokens: Arc<dyn TokenSource>,
        commands: UnboundedReceiver<Command>,
        updates: UnboundedSender<Update>,
    ) -> Self {
        Self {
            ws_url,
            tokens,
            commands,
            updates,
            status: Status::Connecting,
            active: false,
            mirror: false,
            raw: 0,
            queue: Vec::new(),
        }
    }

    pub(super) async fn run(mut self) {
        let mut failures = 0;
        let mut reconnected = false;
        self.tell(Update::Status(self.status));
        loop {
            let attempt = connect(self.ws_url.clone(), Arc::clone(&self.tokens));
            let lost = match self.queueing(attempt).await {
                None => return,
                Some(Err(TokenError::Expired)) => {
                    self.tell(Update::SessionExpired);
                    return;
                }
                Some(Err(TokenError::Unavailable)) => Lost::Closed,
                Some(Ok(socket)) => {
                    log::info!("connected");
                    failures = 0;
                    self.set_status(Status::Open);
                    self.tell(Update::Opened { reconnected });
                    reconnected = true;
                    self.serve(socket).await
                }
            };
            if matches!(lost, Lost::Dropped) {
                return;
            }
            self.set_status(Status::Reconnecting);
            if matches!(lost, Lost::Closed) {
                if !self.wait(backoff(failures)).await {
                    return;
                }
                failures += 1;
            }
        }
    }

    /// Does `work` while taking commands; what they send waits in the queue.
    /// `None`: the connection was dropped.
    async fn queueing<T>(&mut self, work: impl Future<Output = T>) -> Option<T> {
        let mut work = pin!(work);
        loop {
            tokio::select! {
                // Commands first: what was sent before the socket opened has to be
                // in the queue, where a retry replaces the original.
                biased;
                command = self.commands.next() => self.take(command?),
                done = &mut work => return Some(done),
            }
        }
    }

    /// The pause before reconnecting, cut short when the person comes back.
    /// `false`: the connection was dropped.
    async fn wait(&mut self, pause: Duration) -> bool {
        let mut pause = pin!(sleep(pause));
        loop {
            tokio::select! {
                command = self.commands.next() => {
                    let Some(command) = command else { return false };
                    let in_front = matches!(command, Command::Active(true));
                    self.take(command);
                    if in_front {
                        return true;
                    }
                }
                () = &mut pause => return true,
            }
        }
    }

    async fn serve(&mut self, mut socket: Socket) -> Lost {
        // The first probe goes out at once: it tells the server whether to push.
        let mut probe = true;
        let mut ping_at = Instant::now();
        // Set while a probe has had no answer.
        let mut dead_at = None;
        loop {
            if probe {
                let now = Instant::now();
                ping_at = now + HEARTBEAT;
                // A second probe doesn't give the first one more time.
                dead_at.get_or_insert(now + PROBE_TIMEOUT);
            }
            if (probe || !self.queue.is_empty()) && !self.flush(&mut socket, probe).await {
                return Lost::Closed;
            }
            probe = tokio::select! {
                // The socket first: with something to read, it isn't dead.
                biased;
                frame = socket.next() => {
                    match frame {
                        // Ordinary: API Gateway does it after two hours.
                        Some(Ok(Message::Close(_))) => {
                            log::info!("the server closed the connection");
                            // The library has the answer ready; this sends it.
                            let _ = timeout(CLOSE_TIMEOUT, socket.flush()).await;
                            return Lost::Closed;
                        }
                        Some(Ok(frame)) => {
                            dead_at = None;
                            if let Message::Text(text) = &frame {
                                self.receive(text);
                            }
                        }
                        Some(Err(err)) => {
                            log::info!("connection lost: {}", reason(&err));
                            return Lost::Closed;
                        }
                        None => return Lost::Closed,
                    }
                    false
                }
                command = self.commands.next() => {
                    let Some(command) = command else {
                        close(socket).await;
                        return Lost::Dropped;
                    };
                    let before = self.active;
                    self.take(command);
                    self.active != before
                }
                () = sleep_until(dead_at.unwrap_or(ping_at)) => {
                    if dead_at.is_some() {
                        log::info!("the connection stopped answering");
                        return Lost::Silent;
                    }
                    true
                }
            };
        }
    }

    fn take(&mut self, command: Command) {
        match command {
            Command::Active(active) => self.active = active,
            Command::Mirror(on) => self.mirror = on,
            Command::Raw(frame) if self.status == Status::Open => {
                self.raw += 1;
                self.queue.push(Queued {
                    key: format!("raw:{}", self.raw),
                    frame: frame.into(),
                });
            }
            Command::Raw(_) => {}
            // "Is typing" said late is worse than not said.
            Command::Send(action) if action.is_fleeting() && self.status != Status::Open => {}
            Command::Send(action) => {
                let frame = match serde_json::to_string(&action) {
                    Ok(frame) => Utf8Bytes::from(frame),
                    // Strings and enums only: it can't happen.
                    Err(_) => return log::error!("an action couldn't be written as JSON"),
                };
                let key = action.queue_key();
                match self.queue.iter_mut().find(|queued| queued.key == key) {
                    Some(queued) => queued.frame = frame,
                    None => self.queue.push(Queued { key, frame }),
                }
            }
        }
    }

    /// Writes the queue, in order, after a probe if asked. `false`: the socket is
    /// lost, and the queue stays whole for the next one (the server recognizes a
    /// message it already has by its client id).
    async fn flush(&mut self, socket: &mut Socket, probe: bool) -> bool {
        let probe = probe.then_some(self.active);
        let written = timeout(PROBE_TIMEOUT, write(socket, probe, &self.queue)).await;
        match written {
            Ok(Ok(())) => {
                self.queue.clear();
                true
            }
            Ok(Err(err)) => {
                log::info!("connection lost while sending: {}", reason(&err));
                false
            }
            Err(_) => {
                log::info!("connection lost while sending: timeout");
                false
            }
        }
    }

    fn receive(&self, text: &str) {
        let event = serde_json::from_str(text);
        // Also `pong`: proof of life, and that's already noted.
        if matches!(event, Ok(ServerEvent::Unknown)) {
            let kind = serde_json::from_str::<TypeOnly>(text).map(|event| event.kind.to_string());
            let text = text.to_owned();
            match kind {
                Ok(kind) if kind.starts_with("call.") => self.tell(Update::Call(text)),
                Ok(kind) if kind.contains('.') => self.tell(Update::App { kind, text }),
                _ => {}
            }
            return;
        }
        if self.mirror {
            self.tell(Update::Frame(text.to_owned()));
        }
        match event {
            Ok(event) => self.tell(Update::Event(Box::new(event))),
            // Only the type: the error's own text can quote the message.
            Err(_) => match serde_json::from_str::<TypeOnly>(text) {
                Ok(event) => log::warn!("skipped a malformed `{}`", event.kind),
                Err(_) => log::debug!("skipped a frame that isn't an event"),
            },
        }
    }

    fn set_status(&mut self, status: Status) {
        if self.status != status {
            self.status = status;
            self.tell(Update::Status(status));
        }
    }

    fn tell(&self, update: Update) {
        // Nobody listening: the interface is about to drop the connection too.
        let _ = self.updates.unbounded_send(update);
    }
}

#[derive(Deserialize)]
struct TypeOnly<'a> {
    #[serde(rename = "type", borrow)]
    kind: Cow<'a, str>,
}

/// One attempt. Anything but an expired session is worth trying again.
async fn connect(ws_url: String, tokens: Arc<dyn TokenSource>) -> Result<Socket, TokenError> {
    let token = tokens.id_token().await?;
    let Ok(mut url) = Url::parse(&ws_url) else {
        log::error!("the server's address isn't valid");
        return Err(TokenError::Unavailable);
    };
    url.query_pairs_mut().append_pair("token", &token);

    let config = WebSocketConfig::default()
        .read_buffer_size(8 * 1024)
        .write_buffer_size(4 * 1024)
        .max_message_size(Some(MAX_FRAME))
        .max_frame_size(Some(MAX_FRAME));
    let opening = connect_async_with_config(url.as_str(), Some(config), true);
    match timeout(CONNECT_TIMEOUT, opening).await {
        Ok(Ok((socket, _))) => return Ok(socket),
        Ok(Err(err)) => log::info!("couldn't connect: {}", reason(&err)),
        Err(_) => log::info!("couldn't connect: timeout"),
    }
    Err(TokenError::Unavailable)
}

async fn write(socket: &mut Socket, probe: Option<bool>, queue: &[Queued]) -> Result<(), Error> {
    if let Some(active) = probe {
        let ping = format!(r#"{{"action":"ping","active":{active},"probe":true}}"#);
        socket.feed(Message::text(ping)).await?;
    }
    for queued in queue {
        socket.feed(Message::Text(queued.frame.clone())).await?;
    }
    socket.flush().await
}

async fn close(mut socket: Socket) {
    let goodbye = async {
        if socket.close(None).await.is_ok() {
            // Until the server says goodbye too: hanging up with frames still
            // unread would reset the connection before ours arrives.
            while let Some(Ok(_)) = socket.next().await {}
        }
    };
    let _ = timeout(CLOSE_TIMEOUT, goodbye).await;
}

/// Exponential (1 s, 2 s, 4 s … 30 s) with "equal jitter".
fn backoff(failures: u32) -> Duration {
    let ceiling = (1000_u64 << failures.min(5)).min(MAX_BACKOFF_MS);
    Duration::from_millis(ceiling / 2 + rand::random_range(0..=ceiling / 2))
}

/// Enough for the log. An error's own text could carry the URL, and so the token.
fn reason(err: &Error) -> String {
    match err {
        Error::Io(err) => format!("network, {:?}", err.kind()),
        Error::Tls(_) => "TLS".into(),
        Error::Http(response) => format!("HTTP {}", response.status().as_u16()),
        Error::Capacity(_) => "a frame too large".into(),
        _ => "WebSocket protocol".into(),
    }
}
