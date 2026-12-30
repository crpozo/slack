//! Calls. The app rings and says yes or no; the call itself runs in a window of its own
//! with the web app's code (`/call/native`, apps/web/src/lib/nativeCall.ts), in WebView2,
//! which exists only from the moment a call is made or taken until it ends.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui::{Context, Entity, EventEmitter, Subscription, Task};
use serde_json::{Value, json};
use slack_core::Background;
use slack_core::model::dm_peer;
use slack_core::net::Status;
use slack_core::session::TokenSource;

use crate::chat::{Chat, ChatEvent};
use crate::platform::sound;
use crate::platform::webcall::{CallEvent, CallWindow, NORMAL, Page};

/// As the web: the caller gives up after 45 seconds.
const RINGS: Duration = Duration::from_secs(50);
/// WebView2 starts and the page loads; longer than this, it won't.
const LOADS: Duration = Duration::from_secs(20);
/// What hanging up may take after the window is closed by hand.
const HANGS_UP: Duration = Duration::from_secs(3);
/// A finished call's AI notes: the page says when they are sent.
const NOTES: Duration = Duration::from_secs(180);

#[derive(Clone, Debug)]
pub enum CallsEvent {
    /// What's drawn about calls changed: ringing, in one, the channels' calls.
    Changed,
    /// Someone calls: ring, and say so if the window isn't in front.
    Rings {
        title: String,
        body: String,
    },
    StoppedRinging,
    /// Someone started a call in a channel.
    Started {
        channel_id: String,
        title: String,
    },
    Toast(String),
}

pub struct Ringing {
    pub name: String,
    pub video: bool,
    call_id: String,
    channel_id: String,
    from: String,
    /// The offer and what followed it, for the page.
    events: Vec<Value>,
    _gives_up: Task<()>,
}

struct InCall {
    window: CallWindow,
    title: String,
    /// What the page is told to do once it says it's ready.
    begin: Option<Value>,
    /// Over, with its notes still on their way.
    ending: bool,
    _events: Task<()>,
    _limit: Task<()>,
}

pub struct Calls {
    chat: Entity<Chat>,
    background: Background,
    tokens: Arc<dyn TokenSource>,
    page: String,
    data: PathBuf,
    ringing: Option<Ringing>,
    call: Option<InCall>,
    /// How many people are in each channel's call.
    rooms: HashMap<String, usize>,
    _chat: Subscription,
}

impl EventEmitter<CallsEvent> for Calls {}

impl Calls {
    pub fn new(
        chat: Entity<Chat>,
        background: Background,
        tokens: Arc<dyn TokenSource>,
        site: &str,
        data: PathBuf,
        cx: &mut Context<Self>,
    ) -> Self {
        let _chat = cx.subscribe(&chat, |this, chat, event, cx| match event {
            ChatEvent::Call(frame) => this.on_signal(frame, cx),
            ChatEvent::Frame(frame) => this.pass(frame),
            ChatEvent::Status => {
                let open = chat.read(cx).status() == Status::Open;
                this.post(json!({ "kind": if open { "open" } else { "closed" } }));
            }
            _ => {}
        });
        Self {
            chat,
            background,
            tokens,
            page: format!("{site}/call/native"),
            data,
            ringing: None,
            call: None,
            rooms: HashMap::new(),
            _chat,
        }
    }

    pub fn ringing(&self) -> Option<&Ringing> {
        self.ringing.as_ref()
    }

    /// Who the call in progress is with, or its channel.
    pub fn in_call(&self) -> Option<&str> {
        self.call.as_ref().map(|call| call.title.as_str())
    }

    pub fn people_in(&self, channel_id: &str) -> usize {
        self.rooms.get(channel_id).copied().unwrap_or(0)
    }

    pub fn focus(&self) {
        if let Some(call) = &self.call {
            call.window.focus();
        }
    }

    // --- Making and taking calls -----------------------------------------------------------

    /// Calls the other person of a DM, or joins (or starts) a channel's call.
    pub fn start(&mut self, channel_id: &str, video: bool, cx: &mut Context<Self>) {
        if self.call.is_some() || self.ringing.is_some() {
            cx.emit(CallsEvent::Toast("You're already in a call.".into()));
            return;
        }
        let store = &self.chat.read(cx).store;
        let media = if video { "video" } else { "audio" };
        let label = store.label_of(channel_id);
        let (title, call) = match dm_peer(channel_id, &store.me().user_id) {
            Some(peer) => (
                label,
                json!({ "type": "out", "channelId": channel_id, "peerId": peer, "media": media }),
            ),
            None => (
                format!("#{label}"),
                json!({ "type": "room", "channelId": channel_id, "media": media }),
            ),
        };
        self.open_window(title, call, cx);
    }

    pub fn accept(&mut self, cx: &mut Context<Self>) {
        let Some(ringing) = self.stop_ringing(cx) else {
            return;
        };
        let call = json!({ "type": "in", "channelId": ringing.channel_id,
            "events": ringing.events });
        self.open_window(ringing.name, call, cx);
    }

    pub fn decline(&mut self, cx: &mut Context<Self>) {
        if let Some(ringing) = self.stop_ringing(cx) {
            self.refuse(
                &ringing.call_id,
                &ringing.channel_id,
                &ringing.from,
                "declined",
                cx,
            );
        }
    }

    fn refuse(
        &self,
        call_id: &str,
        channel_id: &str,
        to: &str,
        reason: &str,
        cx: &mut Context<Self>,
    ) {
        let decline = json!({ "action": "call", "signal": "decline", "reason": reason,
            "callId": call_id, "channelId": channel_id, "to": to });
        self.chat.read(cx).send_raw(decline.to_string());
    }

    fn stop_ringing(&mut self, cx: &mut Context<Self>) -> Option<Ringing> {
        let ringing = self.ringing.take()?;
        sound::stop_ringing();
        cx.emit(CallsEvent::StoppedRinging);
        cx.emit(CallsEvent::Changed);
        Some(ringing)
    }

    // --- What the server says ----------------------------------------------------------------

    fn on_signal(&mut self, frame: &str, cx: &mut Context<Self>) {
        let Ok(event) = serde_json::from_str::<Value>(frame) else {
            return;
        };
        let text = |key: &str| event[key].as_str().unwrap_or_default().to_owned();
        let me = self.chat.read(cx).store.me().user_id.clone();
        match event["type"].as_str().unwrap_or_default() {
            "call.rooms" => {
                let rooms = event["rooms"].as_array().into_iter().flatten();
                self.rooms = rooms
                    .filter_map(|room| Some((room["channelId"].as_str()?.to_owned(), people(room))))
                    .collect();
                cx.emit(CallsEvent::Changed);
            }
            "call.room" => {
                let channel_id = text("channelId");
                match people(&event["room"]) {
                    0 => self.rooms.remove(&channel_id),
                    count => self.rooms.insert(channel_id.clone(), count),
                };
                cx.emit(CallsEvent::Changed);
                if event["change"] == "started" && text("userId") != me && self.call.is_none() {
                    let store = &self.chat.read(cx).store;
                    let who = store.name_of(&text("userId"));
                    let title = format!("{who} started a call in #{}", store.label_of(&channel_id));
                    cx.emit(CallsEvent::Started { channel_id, title });
                }
            }
            // With the window open, its page answers for itself: "busy", for one.
            "call.offer" if self.call.is_none() && text("from") != me => self.ring(event, cx),
            kind => {
                let ours = self
                    .ringing
                    .as_ref()
                    .is_some_and(|ringing| ringing.call_id == text("callId"));
                let over = ["call.end", "call.decline", "call.answer"].contains(&kind);
                if ours && over {
                    let missed = kind == "call.end" && text("from") != me;
                    if let (Some(ringing), true) = (self.stop_ringing(cx), missed) {
                        let text = format!("Missed call from {}.", ringing.name);
                        cx.emit(CallsEvent::Toast(text));
                    }
                } else if let (true, Some(ringing)) = (ours, &mut self.ringing) {
                    ringing.events.push(event);
                }
            }
        }
        self.pass(frame);
    }

    fn ring(&mut self, offer: Value, cx: &mut Context<Self>) {
        let text = |key: &str| offer[key].as_str().unwrap_or_default().to_owned();
        let (call_id, channel_id, from) = (text("callId"), text("channelId"), text("from"));
        if self.ringing.is_some() {
            return self.refuse(&call_id, &channel_id, &from, "busy", cx);
        }
        let name = self.chat.read(cx).store.name_of(&from);
        let video = offer["media"] == "video";
        let _gives_up = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RINGS).await;
            let _ = this.update(cx, |this, cx| {
                if let Some(ringing) = this.stop_ringing(cx) {
                    let text = format!("Missed call from {}.", ringing.name);
                    cx.emit(CallsEvent::Toast(text));
                }
            });
        });
        let body = if video { "Video call" } else { "Voice call" };
        cx.emit(CallsEvent::Rings {
            title: format!("{name} is calling"),
            body: body.into(),
        });
        self.ringing = Some(Ringing {
            name,
            video,
            call_id,
            channel_id,
            from,
            events: vec![offer],
            _gives_up,
        });
        cx.emit(CallsEvent::Changed);
    }

    // --- The window --------------------------------------------------------------------------

    fn open_window(&mut self, title: String, call: Value, cx: &mut Context<Self>) {
        let (sender, mut events) = mpsc::unbounded();
        let page = Page {
            url: self.page.clone(),
            title: format!("Call · {title}"),
            size: NORMAL,
            script: None,
            private: false,
            frames: None,
            parent: None,
        };
        let window = CallWindow::open(page, self.data.clone(), sender);
        let window = match window {
            Ok(window) => window,
            Err(err) => {
                log::warn!("no call window: {err:#}");
                cx.emit(CallsEvent::Toast("Couldn't open the call window.".into()));
                return;
            }
        };
        let _events = cx.spawn(async move |this, cx| {
            while let Some(event) = events.next().await {
                if this
                    .update(cx, |this, cx| this.on_window(event, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        self.call = Some(InCall {
            window,
            title,
            begin: Some(call),
            ending: false,
            _events,
            _limit: self.close_after(LOADS, "The call window didn't load. Try again.", cx),
        });
        self.chat.read(cx).mirror(true);
        cx.emit(CallsEvent::Changed);
    }

    fn close_after(&self, limit: Duration, says: &'static str, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(limit).await;
            let _ = this.update(cx, |this, cx| {
                this.close(cx);
                if !says.is_empty() {
                    cx.emit(CallsEvent::Toast(says.into()));
                }
            });
        })
    }

    /// Ends the window and with it the browser's processes.
    pub fn close(&mut self, cx: &mut Context<Self>) {
        if self.call.take().is_some() {
            self.chat.read(cx).mirror(false);
            cx.emit(CallsEvent::Changed);
        }
    }

    fn post(&self, message: Value) {
        // Until the page is ready it is told nothing: it gets how things stand then.
        if let Some(call) = self.call.as_ref().filter(|call| call.begin.is_none()) {
            call.window.post(&message);
        }
    }

    fn pass(&mut self, frame: &str) {
        match &mut self.call {
            Some(InCall {
                begin: Some(begin), ..
            }) => {
                // Accepted, and the page is still loading: what the other side sends meanwhile.
                if let (Some(events), Ok(event)) = (
                    begin["events"].as_array_mut(),
                    serde_json::from_str::<Value>(frame),
                ) && event["type"]
                    .as_str()
                    .is_some_and(|kind| kind.starts_with("call."))
                {
                    events.push(event);
                }
            }
            Some(_) => self.post(json!({ "kind": "frame", "data": frame })),
            None => {}
        }
    }

    fn on_window(&mut self, event: CallEvent, cx: &mut Context<Self>) {
        match event {
            CallEvent::Page(message) => self.on_page(message, cx),
            CallEvent::CloseAsked => {
                self.post(json!({ "kind": "hangup" }));
                let closes = self.close_after(HANGS_UP, "", cx);
                if let Some(call) = &mut self.call {
                    call._limit = closes;
                }
            }
            CallEvent::Gone => self.close(cx),
            CallEvent::Failed(text) => {
                self.give_up(cx);
                self.close(cx);
                cx.emit(CallsEvent::Toast(text));
            }
        }
    }

    /// A call that was accepted, with no page to take it: the other person isn't left waiting.
    fn give_up(&self, cx: &mut Context<Self>) {
        let begin = self.call.as_ref().and_then(|call| call.begin.as_ref());
        let Some(offer) = begin.and_then(|begin| begin["events"].get(0)) else {
            return;
        };
        let text = |key: &str| offer[key].as_str().unwrap_or_default().to_owned();
        let (call_id, channel_id, from) = (text("callId"), text("channelId"), text("from"));
        self.refuse(&call_id, &channel_id, &from, "declined", cx);
    }

    fn on_page(&mut self, message: Value, cx: &mut Context<Self>) {
        match message["kind"].as_str().unwrap_or_default() {
            "ready" => {
                let me = self.chat.read(cx).store.me().clone();
                let open = self.chat.read(cx).status() == Status::Open;
                let Some(call) = &mut self.call else { return };
                let Some(begin) = call.begin.take() else {
                    return;
                };
                call._limit = Task::ready(());
                if open {
                    self.post(json!({ "kind": "open" }));
                }
                let me = json!({ "userId": me.user_id, "email": me.email, "role": me.role });
                self.post(json!({ "kind": "start", "me": me, "call": begin }));
            }
            "frame" => {
                if let Some(frame) = message["data"].as_str() {
                    self.chat.read(cx).send_raw(frame.to_owned());
                }
            }
            "token" => {
                let tokens = self.tokens.clone();
                let token = self.background.run(async move { tokens.id_token().await });
                cx.spawn(async move |this, cx| {
                    let token = token.await.ok().and_then(Result::ok);
                    let _ = this.update(cx, |this, _| {
                        this.post(json!({ "kind": "token", "token": token }))
                    });
                })
                .detach();
            }
            "small" => {
                if let Some(call) = &self.call {
                    call.window.set_small(message["on"] == true);
                }
            }
            "over" if message["busy"] == true => {
                let closes = self.close_after(NOTES, "", cx);
                // It says so every second: only the first one counts.
                if let Some(call) = self.call.as_mut().filter(|call| !call.ending) {
                    call.ending = true;
                    call.window.hide();
                    call._limit = closes;
                }
            }
            "over" => self.close(cx),
            _ => {}
        }
    }
}

fn people(room: &Value) -> usize {
    room["participants"].as_array().map_or(0, Vec::len)
}
