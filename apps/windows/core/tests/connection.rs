//! The connection against a real WebSocket server, in this process.

use std::sync::Arc;
use std::time::Duration;

use futures::channel::mpsc::UnboundedReceiver;
use futures::{SinkExt, StreamExt};
use serde_json::Value;
use slack_core::Background;
use slack_core::model::{ClientAction, ServerEvent};
use slack_core::net::{Connection, Update};
use slack_core::session::{BoxFuture, TokenError, TokenSource};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{WebSocketStream, accept_async};

struct Tokens(Result<String, TokenError>);

impl TokenSource for Tokens {
    fn id_token(&self) -> BoxFuture<'_, Result<String, TokenError>> {
        Box::pin(std::future::ready(self.0.clone()))
    }
}

type Socket = WebSocketStream<TcpStream>;

async fn listen() -> (TcpListener, String) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws", listener.local_addr().unwrap());
    (listener, url)
}

fn open(url: String) -> (Connection, UnboundedReceiver<Update>) {
    let tokens = Tokens(Ok("invented".into()));
    Connection::open(&Background::start().unwrap(), url, Arc::new(tokens))
}

/// Nothing here takes seconds: a test that waits longer has failed.
async fn soon<T>(work: impl Future<Output = T>) -> T {
    let limit = Duration::from_secs(4);
    tokio::time::timeout(limit, work).await.expect("timeout")
}

async fn accept(listener: &TcpListener) -> Socket {
    let (stream, _) = soon(listener.accept()).await.unwrap();
    soon(accept_async(stream)).await.unwrap()
}

/// The next frame from the app, heartbeats aside.
async fn next_frame(socket: &mut Socket) -> Value {
    loop {
        let message = soon(socket.next()).await.unwrap().unwrap();
        let frame: Value = serde_json::from_str(&message.into_text().unwrap()).unwrap();
        if frame["action"] != "ping" {
            return frame;
        }
    }
}

async fn until(updates: &mut UnboundedReceiver<Update>, wanted: fn(&Update) -> bool) -> Update {
    loop {
        let update = soon(updates.next()).await.expect("the connection ended");
        if wanted(&update) {
            return update;
        }
    }
}

fn message(client_id: &str) -> ClientAction {
    ClientAction::Message {
        channel_id: "ch_test".into(),
        text: "¿Qué tal, señor Núñez? 👋".into(),
        client_id: client_id.into(),
        attachments: Vec::new(),
        is_secret: false,
        reply_to: None,
        thread: None,
    }
}

#[tokio::test]
async fn a_message_queued_before_the_socket_opens_is_sent_once() {
    let (listener, url) = listen().await;
    let (connection, _updates) = open(url);
    // Nobody has answered the handshake yet: all of this waits.
    connection.send(message("first"));
    connection.send(message("second"));
    connection.send(message("first"));

    let mut socket = accept(&listener).await;
    assert_eq!(next_frame(&mut socket).await["clientId"], "first");
    assert_eq!(next_frame(&mut socket).await["clientId"], "second");
    // A repeated frame would come before this one.
    connection.send(message("third"));
    assert_eq!(next_frame(&mut socket).await["clientId"], "third");
}

#[tokio::test]
async fn reconnects_when_the_socket_is_cut() {
    let (listener, url) = listen().await;
    let (_connection, mut updates) = open(url);
    let socket = accept(&listener).await;
    let first = |update: &Update| matches!(update, Update::Opened { reconnected: false });
    until(&mut updates, first).await;

    drop(socket);
    let _socket = accept(&listener).await;
    let again = |update: &Update| matches!(update, Update::Opened { reconnected: true });
    until(&mut updates, again).await;
}

#[tokio::test]
async fn an_expired_session_stops_the_connection() {
    let tokens = Tokens(Err(TokenError::Expired));
    let background = Background::start().unwrap();
    let url = "ws://127.0.0.1:1/ws".into();
    let (_connection, updates) = Connection::open(&background, url, Arc::new(tokens));
    // It only collects them all if the task has ended.
    let all: Vec<Update> = soon(updates.collect()).await;
    assert!(matches!(all.last(), Some(Update::SessionExpired)));
}

#[tokio::test]
async fn frames_it_does_not_know_are_skipped() {
    let (listener, url) = listen().await;
    let (_connection, mut updates) = open(url);
    let mut socket = accept(&listener).await;
    for frame in [
        r#"{"type":"music.updated","rooms":[]}"#,
        r#"{"type":"pong"}"#,
        r#"{"type":"channel.deleted"}"#,
        r#"{"message":"Internal server error"}"#,
        "not JSON",
        r#"{"type":"channel.deleted","channelId":"ch_test"}"#,
    ] {
        socket.send(Message::text(frame)).await.unwrap();
    }
    let first = until(&mut updates, |update| matches!(update, Update::Event(_))).await;
    let Update::Event(event) = first else {
        unreachable!()
    };
    let ServerEvent::ChannelDeleted { channel_id } = *event else {
        panic!("another event came first")
    };
    assert_eq!(channel_id, "ch_test");
}
